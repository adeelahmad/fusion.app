"""An important email tells the owner's phone (ADR-199), on the real binary: a scripted mail server that says when mail
comes, a stand-in for Apple's service that takes what Fusion sends, and a stand-in phone that unlocks it.

What's checked: which mail tells and which doesn't, how long it takes, that nothing readable passes the service, one
notice for what came while the computer was away, an email put right, quiet hours, and a phone that's gone.

On a copy of the HTTP fixture (invented people and mail; never real data).

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/important_mail_e2e.py

Needs Python's `cryptography`, for the phone's half. HOLD=1 keeps it running until there is a file `go-on` in the work folder, to look at the pages.
Work folder: IMPORTANT_WORK, else PARITY_FIXTURES/important-e2e; removed at the end unless KEEP=1."""
import base64
import http.server
import os
import re
import shutil
import socketserver
import sys
import threading
import time
from email.utils import formatdate
from pathlib import Path

from cryptography.hazmat.primitives import hashes, hmac, serialization
from cryptography.hazmat.primitives.asymmetric import ec, utils
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDFExpand

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("IMPORTANT_WORK") or base.FIXTURES / "important-e2e")
check = base.check


def comes(what, get, ok, seconds=30):
    """Checked, once it's so."""
    last = base.until(what, get, ok, seconds, 0.3)
    check(ok(last), what)


ME = "me@example.org"
CLARA = "Clara Moss <clara@example.net>"
BANK = "Mill Bank <no-reply@bank.example>"
PASS = "Authentication-Results: localhost; dmarc=pass header.from=bank.example\r\n"


def b64(raw):
    return base64.urlsafe_b64encode(raw).rstrip(b"=").decode()


def unb64(text):
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


class Mailbox(socketserver.ThreadingTCPServer):
    """Just enough IMAP4rev1 with IDLE, in two folders."""
    allow_reuse_address = daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), Session)
        self.mail, self.bell = {"INBOX": [], "Sent": []}, threading.Condition()

    def come(self, sender, subject, body="Hello.", ago=0, folder="INBOX", more="", number=None):
        number = number or sum(map(len, self.mail.values())) + 1
        to = CLARA if ME in sender else ME
        raw = (f"{more}From: {sender}\r\nTo: {to}\r\nSubject: {subject}\r\nDate: {formatdate(time.time() - ago)}\r\n"
               f"Message-ID: <m{number}@mail.example>\r\n\r\n{body}\r\n").encode()
        with self.bell:
            self.mail[folder].append(raw)
            self.bell.notify_all()
        return time.time()


class Session(socketserver.StreamRequestHandler):
    def handle(self):
        box, folder = self.server, "INBOX"
        def say(*lines):
            self.wfile.write("".join(line + "\r\n" for line in lines).encode())
        say("* OK [CAPABILITY IMAP4rev1 IDLE] ready")
        while line := self.rfile.readline().decode().strip():
            tag, command = line.split(" ", 1)
            c = command.upper()
            if c == "IDLE":
                say("+ idling")
                n = len(box.mail[folder])
                over = threading.Event()

                def tell():
                    with box.bell:
                        while not over.is_set():
                            if len(box.mail[folder]) > n:
                                say(f"* {len(box.mail[folder])} EXISTS")
                                return
                            box.bell.wait(1)
                t = threading.Thread(target=tell, daemon=True)
                t.start()
                gone = not self.rfile.readline()
                over.set()
                t.join()
                if gone:
                    return
                say(f"{tag} OK done")
            elif c.startswith("LOGIN"):
                say(f"{tag} OK in" if command.endswith('"pass word"') else f"{tag} NO")
            elif c.startswith("CAPABILITY"):
                say("* CAPABILITY IMAP4rev1 IDLE", f"{tag} OK")
            elif c.startswith("SELECT"):
                folder = command.split(" ", 1)[1].strip('"')
                n = len(box.mail[folder])
                say(f"* {n} EXISTS", "* OK [UIDVALIDITY 7] ok", f"* OK [UIDNEXT {n + 1}] ok", f"{tag} OK [READ-WRITE] in")
            elif c.startswith("UID SEARCH UID "):
                start = int(c[15:].split(":")[0])
                n = len(box.mail[folder])
                uids = [u for u in range(1, n + 1) if u >= start] or ([n] if n else [])
                say("* SEARCH " + " ".join(map(str, uids)), f"{tag} OK")
            elif c.startswith("UID FETCH "):
                uid, item = c[10:].split(" ", 1)
                raw = box.mail[folder][int(uid) - 1]
                if item == "RFC822.SIZE":
                    say(f"* 1 FETCH (UID {uid} RFC822.SIZE {len(raw)})", f"{tag} OK")
                else:
                    self.wfile.write(f"* 1 FETCH (UID {uid} BODY[] {{{len(raw)}}}\r\n".encode() + raw + b")\r\n")
                    say(f"{tag} OK")
            elif c.startswith("LOGOUT"):
                say("* BYE", f"{tag} OK")
                return
            else:
                say(f"{tag} OK")


class Service(http.server.ThreadingHTTPServer):
    """Where Apple's service would be."""
    daemon_threads = True

    def __init__(self):
        self.got, self.status = [], 201
        service = self

        class Take(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                body = self.rfile.read(int(self.headers["Content-Length"]))
                service.got.append((time.time(), self.headers, body))
                self.send_response(service.status)
                self.send_header("Content-Length", "0")
                self.end_headers()

            def log_message(self, *_):
                pass
        super().__init__(("127.0.0.1", 0), Take)


class Phone:
    """What a browser does: keys of its own, and RFC 8291 to read what comes."""

    def __init__(self):
        self.key, self.auth = ec.generate_private_key(ec.SECP256R1()), os.urandom(16)
        self.public = self.raw(self.key.public_key())

    @staticmethod
    def raw(public):
        return public.public_bytes(serialization.Encoding.X962, serialization.PublicFormat.UncompressedPoint)

    def subscription(self, at):
        return {"endpoint": at, "keys": {"p256dh": b64(self.public), "auth": b64(self.auth)}}

    def read(self, body):
        def mac(key, data):
            h = hmac.HMAC(key, hashes.SHA256())
            h.update(data)
            return h.finalize()

        def out(key, info, n):
            return HKDFExpand(hashes.SHA256(), n, info).derive(key)
        salt, n = body[:16], body[20]
        theirs, locked = body[21:21 + n], body[21 + n:]
        shared = self.key.exchange(ec.ECDH(), ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), theirs))
        ikm = out(mac(self.auth, shared), b"WebPush: info\0" + self.public + theirs, 32)
        prk = mac(salt, ikm)
        clear = AESGCM(out(prk, b"Content-Encoding: aes128gcm\0", 16)).decrypt(
            out(prk, b"Content-Encoding: nonce\0", 12), locked, None)
        return base.json.loads(clear.rstrip(b"\0")[:-1])


def signed(headers, key):
    """Signed by the key the page was given, for this service (RFC 8292)."""
    token, k = re.match(r"vapid t=(\S+), k=(\S+)$", headers["Authorization"]).groups()
    said, sig = token.rsplit(".", 1)
    sig = unb64(sig)
    der = utils.encode_dss_signature(int.from_bytes(sig[:32], "big"), int.from_bytes(sig[32:], "big"))
    ec.EllipticCurvePublicKey.from_encoded_point(ec.SECP256R1(), unb64(k)).verify(der, said.encode(), ec.ECDSA(hashes.SHA256()))
    return k == key


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    mail, service, phone = Mailbox(), Service(), Phone()
    for s in (mail, service):
        threading.Thread(target=s.serve_forever, daemon=True).start()
    at = f"http://127.0.0.1:{service.server_address[1]}"
    env["FUSION_PUSH_STAND_IN"] = at
    app = base.App(env, home)
    app.start()

    def told(n, seconds=20):
        """The n-th notice sent, as the phone reads it."""
        base.until(f"notice {n} reaches the service", lambda: len(service.got), lambda c: c >= n, seconds, 0.1)
        when, headers, body = service.got[n - 1]
        return when, headers, body, phone.read(body)["notification"]
    try:
        st, v = app.api("GET", "/api/push")
        check(st == 200 and len(unb64(v["key"])) == 65 and v["devices"] == [], f"a key, and no phone yet ({st} {v})")
        st, no = app.api("POST", "/api/push/devices", {"subscription": phone.subscription("https://example.com/x"),
                                                       "origin": "https://fusion.example.org"})
        check(st == 400, f"only the makers' own services are sent to ({st} {no})")
        st, v = app.api("POST", "/api/push/devices", {"subscription": phone.subscription(at + "/phone"), "name": "iPhone",
                                                      "origin": "https://fusion.example.org"})
        check(st == 200 and v["devices"][0]["name"] == "iPhone" and "/phone" not in base.json.dumps(v), f"a phone added ({st} {v})")
        device, key = v["id"], v["key"]
        st, v = app.api("POST", f"/api/push/devices/{device}/test", {})
        *_, note = told(1)
        check(v["sent"] and "reach" in note["title"], f"a test reaches it ({note})")

        # mail from before the account was added: judged, not told
        old = 40 * 86400
        mail.come(BANK, "Welcome", ago=old, more=PASS)
        mail.come(ME, "Saturday", "Are you coming?", ago=3 * 86400, folder="Sent", number=100)
        st, v = app.api("POST", "/api/mail/accounts", {
            "id": "home", "title": "Home", "host": "localhost", "port": mail.server_address[1], "tls": "none", "user": ME,
            "secret": "pass word", "folders": ["Sent"], "backfill": True})
        check(st == 200, f"the account added ({st} {str(v)[:300]})")
        base.until("its mail is in the Inbox", lambda: app.api("GET", "/api/mail/inbox?show=all")[1]["total"], lambda n: n == 2, 60, 0.5)

        sent = mail.come("Shop <news@shop.example>", "Half price", more="List-Unsubscribe: <mailto:x@shop.example>\r\n")
        mail.come("Sam Reed <sam@example.net>", "Hello", "A word about our services.")
        sent = mail.come(CLARA, "Re: Saturday", "Yes! See you at ten.", more="In-Reply-To: <m100@mail.example>\r\n")
        when, headers, body, note = told(2)
        check(note["title"] == "Clara Moss" and note["body"].startswith("Re: Saturday"), f"an answer tells the phone ({note})")
        print(f"     {when - sent:.1f} s after the mail server had it")
        check(when - sent < 10, f"in seconds ({when - sent:.1f})")
        check(b"Clara" not in body and b"Saturday" not in body, "the service can't read who or what")
        check(signed(headers, key) and headers["Urgency"] == "high", "signed by this Fusion, and marked as one that can't wait")
        check(re.match(r"https://fusion\.example\.org/inbox\?id=\d+$", note["navigate"]), f"a tap opens the email ({note['navigate']})")
        check(len(service.got) == 2, "the shop's and the stranger's tell nothing")

        sent = mail.come(BANK, "Your payment failed", "We could not take your payment.", more=PASS)
        *_, note = told(3)
        check(note["title"] == "Mill Bank", f"a warning from a bank known before ({note})")
        mail.come(BANK, "Your payment failed again", "Click here.")
        base.until("one pretending to be the bank is in the Inbox", lambda: app.api("GET", "/api/mail/inbox?show=all")[1]["total"],
                   lambda n: n == 7, 30, 0.3)
        time.sleep(1)
        check(len(service.got) == 3, "and tells nothing")

        # what counts, in the page's words, and put right
        st, v = app.api("GET", "/api/mail/important")
        last = {m["subject"]: m for m in v["last"]}
        check(st == 200 and set(last) == {"Re: Saturday", "Your payment failed"} and all(m["important_why"] for m in v["last"]),
              f"both listed, with why ({v})")
        st, m = app.api("PUT", f"/api/mail/inbox/{last['Your payment failed']['id']}/important", {"important": False, "sender": True})
        check(st == 200 and m["important"] is False, f"not important, nor anything from there ({st} {m})")
        st, v = app.api("PUT", "/api/mail/important", {"words": ["boiler"]})
        check(st == 200 and v["settings"]["never"] == ["no-reply@bank.example"], f"a word of one's own ({st} {v.get('settings')})")
        mail.come(BANK, "Your payment failed once more", more=PASS)
        mail.come("Sam Reed <sam@example.net>", "The boiler", "It is fixed.")
        *_, note = told(4)
        check(note["body"].startswith("The boiler"), f"the word tells, the bank doesn't ({note})")

        # while this computer is off
        app.stop()
        for n, ago in ((1, 3 * 3600), (2, 2 * 3600)):
            mail.come(CLARA, f"Re: Saturday, part {n}", "And bring cake.", ago=ago, more="In-Reply-To: <m100@mail.example>\r\n")
        app.start()
        comes("one notice for both, once it's settled", lambda: phone.read(service.got[-1][2])["notification"]["title"],
                   lambda t: t.startswith("2 important emails"), 60)
        tags = {phone.read(g[2])["notification"]["tag"] for g in service.got[4:]}
        check(len(tags) == 1, f"in one place on the phone ({tags})")
        before = len(service.got)

        # quiet hours, then a phone that's gone
        st, _ = app.api("PUT", "/api/notifications/settings", {"quiet": {"on": True, "from": "00:00", "to": "00:00"}})
        mail.come(CLARA, "Re: Saturday, late", more="In-Reply-To: <m100@mail.example>\r\n")
        comes("a late one in the bell", lambda: base.json.dumps(app.api("GET", "/api/notifications")[1]), lambda t: "Saturday, late" in t)
        time.sleep(1)
        check(st == 200 and len(service.got) == before, "quiet hours: in the bell, not on the phone")
        app.api("PUT", "/api/notifications/settings", {"quiet": {"on": False}})
        if os.environ.get("HOLD") == "1":
            print(f"\nhttp://127.0.0.1:{app.port}  (log {app.log})\na file go-on in {base.WORK} ends it", flush=True)
            while not (base.WORK / "go-on").exists():
                time.sleep(0.5)
        service.status = 410
        mail.come(CLARA, "Re: Saturday, early", more="In-Reply-To: <m100@mail.example>\r\n")
        comes("a phone that took Fusion off is known to be gone", lambda: app.api("GET", "/api/push")[1]["devices"][0]["gone"],
              bool)
        st, v = app.api("DELETE", f"/api/push/devices/{device}")
        check(st == 200 and v["devices"] == [], f"and is taken off the list ({st})")
        log = Path(app.log).read_text(errors="replace")
        check(b64(phone.auth) not in log and at + "/phone" not in log, "neither its address nor its secret is in the log")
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
