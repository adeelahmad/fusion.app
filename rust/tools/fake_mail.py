"""An email account in memory, for tests and pictures: IMAP with folders (LIST with what each is for, STATUS, SELECT,
FETCH, STORE, SEARCH, MOVE, UID EXPUNGE, APPEND, CREATE, IDLE) and SMTP, both on 127.0.0.1 without TLS. Every message
is invented by whoever uses it. No real mail server is ever spoken to.

    with FakeMail("john@example.com", "secret") as m:
        m.put("INBOX", raw_bytes, seen=False)
        m.imap, m.smtp          # the ports
        m.sent                  # what was sent: [{"from", "to": [...], "raw"}]
"""
import re
import socketserver
import threading
import time

FOLDERS = [("INBOX", ""), ("Sent", "\\Sent"), ("Drafts", "\\Drafts"), ("Archive", "\\Archive"), ("Trash", "\\Trash"), ("Junk", "\\Junk")]


class Folder:
    def __init__(self, special):
        self.special, self.next, self.has = special, 1, []


class FakeMail:
    def __init__(self, user, password, folders=(), sent_by_server=False):
        self.user, self.password = user, password
        self.lock = threading.RLock()
        self.folders = {n: Folder(s) for n, s in [*FOLDERS, *((f, "") for f in folders)]}
        self.sent, self.refuse, self.changes = [], None, 0
        outer = self

        class Imap(socketserver.StreamRequestHandler):
            def handle(self):
                outer.speak_imap(self)

        class Smtp(socketserver.StreamRequestHandler):
            def handle(self):
                outer.speak_smtp(self)

        class Server(socketserver.ThreadingTCPServer):
            daemon_threads = True
            allow_reuse_address = True

        self.servers = [Server(("127.0.0.1", 0), Imap), Server(("127.0.0.1", 0), Smtp)]
        self.imap, self.smtp = (s.server_address[1] for s in self.servers)
        for s in self.servers:
            threading.Thread(target=s.serve_forever, daemon=True).start()

    def __enter__(self):
        return self

    def __exit__(self, *_):
        for s in self.servers:
            s.shutdown()

    def put(self, folder, raw, seen=False, starred=False):
        if isinstance(raw, str):
            raw = raw.encode()
        raw = re.sub(rb"\r?\n", b"\r\n", raw)
        with self.lock:
            f = self.folders[folder]
            flags = ({"\\Seen"} if seen else set()) | ({"\\Flagged"} if starred else set())
            f.has.append({"uid": f.next, "flags": flags, "raw": raw})
            f.next += 1
            self.changes += 1
            return f.next - 1

    def holds(self, folder):
        with self.lock:
            return [m["raw"] for m in self.folders[folder].has]

    def subjects(self, folder):
        out = []
        for raw in self.holds(folder):
            m = re.search(rb"^Subject: (.*?)\r\n", raw, re.M)
            out.append(m.group(1).decode() if m else "")
        return out

    def flags(self, folder, words):
        with self.lock:
            return next((set(m["flags"]) for m in self.folders[folder].has if words.encode() in m["raw"]), None)

    # ------------------------------------------------------------------------------------------------ IMAP

    def speak_imap(self, h):
        say = lambda t: (h.wfile.write(t if isinstance(t, bytes) else t.encode()), h.wfile.flush())
        say("* OK ready\r\n")
        at = None
        while line := h.rfile.readline():
            while m := re.search(rb"\{(\d+)(\+?)\}\r\n$", line):  # a literal, as APPEND has
                if not m.group(2):
                    say("+ go on\r\n")
                line += h.rfile.read(int(m.group(1))) + h.rfile.readline()
            tag, _, rest = line.rstrip(b"\r\n").partition(b" ")
            tag, words = tag.decode(), rest.decode("utf-8", "replace")
            verb = words.split(" ")[0].upper()
            uid = verb == "UID"
            if uid:
                words = words[4:]
                verb = words.split(" ")[0].upper()
            args = words[len(verb):].strip()
            ok = lambda t="done": say(f"{tag} OK {t}\r\n")
            if verb == "CAPABILITY":
                say("* CAPABILITY IMAP4rev1 IDLE MOVE UIDPLUS SPECIAL-USE\r\n")
                ok()
            elif verb == "LOGIN":
                given = re.findall(r'"([^"]*)"|(\S+)', args)
                given = [a or b for a, b in given]
                if given == [self.user, self.password]:
                    ok()
                else:
                    say(f"{tag} NO [AUTHENTICATIONFAILED] wrong password\r\n")
            elif verb == "LIST":
                with self.lock:
                    for n, f in self.folders.items():
                        say(f'* LIST ({f.special}) "/" "{n}"\r\n')
                ok()
            elif verb == "STATUS":
                name = self.name(args)
                with self.lock:
                    f = self.folders.get(name)
                    if f:
                        new = sum("\\Seen" not in m["flags"] for m in f.has)
                        say(f'* STATUS "{name}" (MESSAGES {len(f.has)} UIDNEXT {f.next} UIDVALIDITY 7 UNSEEN {new})\r\n')
                ok() if f else say(f"{tag} NO no such folder\r\n")
            elif verb in ("SELECT", "EXAMINE"):
                name = self.name(args)
                with self.lock:
                    f = self.folders.get(name)
                    if f:
                        at = name
                        say(f"* FLAGS (\\Seen \\Flagged \\Deleted)\r\n* {len(f.has)} EXISTS\r\n* 0 RECENT\r\n"
                            f"* OK [UIDVALIDITY 7] ok\r\n* OK [UIDNEXT {f.next}] ok\r\n")
                ok("[READ-WRITE] open") if f else say(f"{tag} NO no such folder\r\n")
            elif verb == "CREATE":
                self.folders.setdefault(self.name(args), Folder(""))
                ok()
            elif verb == "FETCH":
                self.fetch(say, at, args)
                ok()
            elif verb == "SEARCH":
                say("* SEARCH" + "".join(f" {u}" for u in self.search(at, args)) + "\r\n")
                ok()
            elif verb == "STORE":
                m = re.match(r"(\S+) ([+-]?)FLAGS(?:\.SILENT)? \((.*)\)", args)
                with self.lock:
                    for x in self.those(at, m.group(1)):
                        given = set(m.group(3).split())
                        x["flags"] = x["flags"] | given if m.group(2) == "+" else x["flags"] - given
                ok()
            elif verb in ("MOVE", "COPY"):
                which, name = args.split(" ", 1)
                name = self.name(name)
                if self.refuse:
                    say(f"{tag} NO {self.refuse}\r\n")
                elif name not in self.folders:
                    say(f"{tag} NO [TRYCREATE] no such folder\r\n")
                else:
                    with self.lock:
                        for x in self.those(at, which):
                            if verb == "MOVE":
                                self.folders[at].has.remove(x)
                            to = self.folders[name]
                            to.has.append({**x, "uid": to.next, "flags": set(x["flags"])})
                            to.next += 1
                    ok()
            elif verb == "EXPUNGE":
                with self.lock:
                    gone = [x for x in (self.those(at, args) if uid else self.folders[at].has) if "\\Deleted" in x["flags"]]
                    self.folders[at].has = [x for x in self.folders[at].has if x not in gone]
                ok()
            elif verb == "APPEND":
                head, _, raw = rest.partition(b"}")
                raw = raw.lstrip(b"+").removeprefix(b"\r\n")
                size = int(re.search(rb"\{(\d+)$", head).group(1))
                name = self.name(head.decode().split(" ", 1)[1])
                if name in self.folders:
                    self.put(name, raw[:size], seen="\\Seen" in head.decode())
                    ok()
                else:
                    say(f"{tag} NO [TRYCREATE] no such folder\r\n")
            elif verb == "IDLE":
                say("+ idling\r\n")
                self.idle(h, say, at)
                ok()
            elif verb == "LOGOUT":
                say("* BYE\r\n")
                ok()
                return
            else:
                ok()

    def idle(self, h, say, at):
        done = threading.Event()

        def tell():
            was = self.changes
            while not done.wait(0.2):
                if self.changes != was:
                    was = self.changes
                    try:
                        say(f"* {len(self.folders[at].has)} EXISTS\r\n")
                    except OSError:
                        return
        threading.Thread(target=tell, daemon=True).start()
        h.rfile.readline()
        done.set()

    @staticmethod
    def name(args):
        m = re.match(r'"((?:[^"\\]|\\.)*)"|(\S+)', args)
        return (m.group(1) if m.group(1) is not None else m.group(2)).replace('\\"', '"') if m else ""

    def those(self, at, which):
        has = self.folders[at].has
        top = max((m["uid"] for m in has), default=0)
        want = set()
        for part in which.split(","):
            a, _, b = part.partition(":")
            a = top if a == "*" else int(a)
            b = a if not b else top if b == "*" else int(b)
            want.update(range(min(a, b), max(a, b) + 1))
        return [m for m in has if m["uid"] in want]

    def fetch(self, say, at, args):
        which, what = args.split(" ", 1)
        with self.lock:
            has = list(self.folders[at].has)
            for x in self.those(at, which):
                out = [f"UID {x['uid']}".encode()]
                if "FLAGS" in what:
                    out.append(b"FLAGS (" + " ".join(sorted(x["flags"])).encode() + b")")
                if "RFC822.SIZE" in what:
                    out.append(f"RFC822.SIZE {len(x['raw'])}".encode())
                if m := re.search(r"HEADER\.FIELDS \(([^)]*)\)", what):
                    names = m.group(1).upper().split()
                    head = re.sub(rb"\r\n[ \t]+", b" ", x["raw"].split(b"\r\n\r\n", 1)[0])
                    kept = b"".join(l + b"\r\n" for l in head.split(b"\r\n") if l.split(b":")[0].decode("latin-1").upper() in names) + b"\r\n"
                    out.append(f"BODY[HEADER.FIELDS ({' '.join(names)})] {{{len(kept)}}}\r\n".encode() + kept)
                elif "BODY" in what:
                    out.append(f"BODY[] {{{len(x['raw'])}}}\r\n".encode() + x["raw"])
                say(f"* {has.index(x) + 1} FETCH (".encode() + b" ".join(out) + b")\r\n")

    def search(self, at, args):
        with self.lock:
            has = self.folders[at].has
            if m := re.search(r'HEADER MESSAGE-ID "([^"]*)"', args, re.I):
                return [x["uid"] for x in has if m.group(1).encode() in x["raw"]]
            if m := re.search(r"UID (\S+)", args):
                return [x["uid"] for x in self.those(at, m.group(1))]
            return [x["uid"] for x in has]

    # ------------------------------------------------------------------------------------------------ SMTP

    def speak_smtp(self, h):
        say = lambda t: (h.wfile.write((t + "\r\n").encode()), h.wfile.flush())
        say("220 ready")
        who, to = "", []
        while line := h.rfile.readline().decode("utf-8", "replace").strip():
            verb = line.split(" ")[0].upper()
            if verb == "EHLO":
                say("250-localhost\r\n250-8BITMIME\r\n250-SMTPUTF8\r\n250 AUTH PLAIN LOGIN")
            elif verb == "AUTH":
                say("235 welcome")
            elif verb == "MAIL":
                who, to = re.search(r"<(.*?)>", line).group(1), []
                say("250 ok")
            elif verb == "RCPT":
                a = re.search(r"<(.*?)>", line).group(1)
                if a.startswith("nobody@"):
                    say("550 no such person here")
                else:
                    to.append(a)
                    say("250 ok")
            elif verb == "DATA":
                say("354 go on")
                raw = b""
                while (l := h.rfile.readline()) != b".\r\n":
                    raw += l[1:] if l.startswith(b"..") else l
                self.sent.append({"from": who, "to": to, "raw": raw, "at": time.time()})
                say("250 taken")
            elif verb == "QUIT":
                say("221 bye")
                return
            else:
                say("250 ok")
