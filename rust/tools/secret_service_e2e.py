#!/usr/bin/env python3
"""Secrets kept on Linux by one Fusion, used by another, in a real Secret Service (GNOME Keyring).

    python3 -I rust/tools/secret_service_e2e.py OLD NEW

OLD and NEW are cargo target folders, each holding debug/examples/vault_try (rust/config) and, to check the
desktop app's entries too, debug/examples/keychain_try (desktop/desktop-core, feature web-wrapper). Build them
from the two versions; copy the examples into a version from before they were there.

It starts a D-Bus and a GNOME Keyring of its own in a temporary folder, with invented secrets, and stops them
at the end: the computer's own keyring is never touched. Needs dbus-daemon, gnome-keyring-daemon and secret-tool
(Debian and Ubuntu: dbus, gnome-keyring, libsecret-tools).

Checked: what OLD kept, NEW finds, changes and deletes; the same after going back; both open at once; after the
keyring restarts; no item left twice; and a D-Bus message with an unknown flag or header field (RUSTSEC-2026-0724),
after which NEW still reaches the keyring.
"""

import os
import queue
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

FAILED = []


def check(what, ok, detail=""):
    print(("ok    " if ok else "WRONG ") + what + ("" if ok else f": {detail}"), flush=True)
    if not ok:
        FAILED.append(what)


class Talk:
    """One of the examples, open, answering a line at a time."""

    def __init__(self, program, arg, env):
        self.p = subprocess.Popen([program, str(arg)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, env=env, text=True)
        self.lines = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.p.stdout:
            self.lines.put(line.rstrip("\n"))

    def __call__(self, line, wait=8):
        try:
            self.p.stdin.write(line + "\n")
            self.p.stdin.flush()
            return self.lines.get(timeout=wait)
        except (queue.Empty, BrokenPipeError):
            return "no answer"

    def close(self):
        self.p.kill()
        self.p.wait()


class Session:
    """A D-Bus and a GNOME Keyring of our own."""

    def __init__(self, folder):
        self.folder = folder
        self.socket = folder / "bus"
        self.bus = subprocess.Popen(["dbus-daemon", "--session", "--nofork", "--nopidfile", f"--address=unix:path={self.socket}"], stderr=subprocess.DEVNULL)
        for _ in range(100):
            if self.socket.exists():
                break
            time.sleep(0.05)
        run = folder / "run"
        run.mkdir(mode=0o700)
        self.env = {
            "PATH": os.environ["PATH"],
            "HOME": str(folder),
            "XDG_DATA_HOME": str(folder / "data"),
            "XDG_RUNTIME_DIR": str(run),
            "TMPDIR": str(folder),
            "DBUS_SESSION_BUS_ADDRESS": f"unix:path={self.socket}",
        }
        self.keyring = None
        self.start_keyring()

    def start_keyring(self):
        self.keyring = subprocess.Popen(
            ["gnome-keyring-daemon", "--foreground", "--unlock", "--components=secrets"],
            stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, env=self.env,
        )
        self.keyring.stdin.write(b"invented")
        self.keyring.stdin.close()
        for _ in range(100):
            if subprocess.run(["secret-tool", "store", "--label=ready", "ready", "yes"], input=b"1", env=self.env, capture_output=True).returncode == 0:
                return
            time.sleep(0.1)
        raise SystemExit("the keyring didn't start")

    def restart_keyring(self):
        self.keyring.terminate()
        self.keyring.wait()
        self.start_keyring()

    def items(self, *attributes):
        """How many items have these attributes, as another program (libsecret) sees them."""
        out = subprocess.run(["secret-tool", "search", "--all", *attributes], env=self.env, capture_output=True)
        return out.stdout.count(b"label = ")

    def stop(self):
        for p in (self.keyring, self.bus):
            p.terminate()
            p.wait()


class Wire:
    """Just enough of D-Bus to send a message no library would."""

    def __init__(self, path):
        self.s = socket.socket(socket.AF_UNIX)
        self.s.settimeout(5)
        self.s.connect(str(path))
        self.s.sendall(b"\0AUTH EXTERNAL " + str(os.getuid()).encode().hex().encode() + b"\r\n")
        self.s.recv(512)
        self.s.sendall(b"BEGIN\r\n")
        self.serial = 0
        self.call("Hello")

    def message(self, kind, fields, body=b"", flags=0):
        self.serial += 1
        array = b""
        for code, sig, value in fields:
            array += b"\0" * (-len(array) % 8) + bytes([code, len(sig)]) + sig + b"\0"
            if sig == b"g":
                array += bytes([len(value)]) + value + b"\0"
            else:
                array += b"\0" * (-len(array) % 4) + struct.pack("<I", len(value)) + value + b"\0"
        head = b"l" + bytes([kind, flags, 1]) + struct.pack("<III", len(body), self.serial, len(array)) + array
        self.s.sendall(head + b"\0" * (-len(head) % 8) + body)
        return self.serial

    def take(self, n):
        out = b""
        while len(out) < n:
            got = self.s.recv(n - len(out))
            if not got:
                raise ConnectionError("the bus closed the connection")
            out += got
        return out

    def call(self, member, name=None):
        body = b"" if name is None else struct.pack("<I", len(name)) + name.encode() + b"\0"
        bus = b"org.freedesktop.DBus"
        fields = [(1, b"o", b"/org/freedesktop/DBus"), (2, b"s", bus), (3, b"s", member.encode()), (6, b"s", bus)]
        self.message(1, fields + ([(8, b"g", b"s")] if name else []), body)
        while True:
            head = self.take(16)
            length, _, array = struct.unpack("<III", head[4:])
            rest = self.take(array + (-array % 8) + length)
            if head[1] in (2, 3):
                return head[1], rest[array + (-array % 8):]

    def names(self):
        _, body = self.call("ListNames")
        out, at = set(), 4
        while at < len(body):
            at += -at % 4
            n = struct.unpack_from("<I", body, at)[0]
            out.add(body[at + 4:at + 4 + n].decode())
            at += 5 + n
        return out

    def odd(self, to, field=False, flag=False):
        fields = [(1, b"o", b"/a"), (2, b"s", b"a.b"), (3, b"s", b"Odd"), (6, b"s", to.encode())]
        if field:
            fields.append((42, b"s", b"new"))
        self.message(4, fields, flags=0x80 if flag else 0)


def vault(session, old, new):
    home = session.folder / "home"
    (home / "tune").mkdir(parents=True)
    small, long = b"ai_api_key: invented-1\n".hex(), bytes(range(256)).hex() * 20
    binary = bytes([0, 255, 10, 13, 0, 128]).hex()
    (home / "secrets.yml").write_bytes(bytes.fromhex(small))
    (home / "tune/hub.json").write_bytes(bytes.fromhex(long))
    (home / "node.key").write_bytes(bytes.fromhex(binary))
    (home / "datasets.key").write_bytes(b"")
    kept = {"secrets.yml": small, "tune/hub.json": long, "node.key": binary, "datasets.key": ""}

    def start(which):
        return Talk(which / "debug/examples/vault_try", home, session.env)

    def same(who, talk):
        got = {f: talk(f"read {f}")[2:].strip() for f in kept}
        check(f"{who} finds and reads every secret", got == kept, [f for f in kept if got[f] != kept[f]])

    def change(who, talk):
        kept["secrets.yml"] = f"ai_api_key: by {who}\n".encode().hex()
        kept["mail-secrets.json"] = f'{{"by": "{who}"}}'.encode().hex()
        for f in ("secrets.yml", "mail-secrets.json"):
            check(f"{who} changes or adds {f}", talk(f"write {f} {kept[f]}") == "= true")

    a = start(old)
    check("the old version moves four files in", a("enable").count(".") == 4)
    check("none stays on disk", not any((home / f).exists() for f in kept))
    pieces = session.items("service", "Fusion")
    check("they are six items there, the long one in three pieces", pieces == 6, pieces)
    same("the old version", a)
    a.close()

    b = start(new)
    check("the new version reaches the store", b("probe") == "= ok")
    same("the new version", b)
    change("the new version", b)
    check("no item is there twice", session.items("service", "Fusion") == pieces + 1, session.items("service", "Fusion"))
    session.restart_keyring()
    b.close()
    b = start(new)
    same("the new version, after the keyring restarts,", b)
    b.close()

    a = start(old)
    same("the old version, gone back to,", a)
    change("the old version", a)
    b = start(new)
    same("the new version, with the old one open,", b)
    check("the new version deletes one", b("remove node.key") == "= ok" and b("read node.key") == "= none")
    check("and it is gone from the store", session.items("service", "Fusion", "username", f"{home}/node.key") == 0)
    del kept["node.key"]
    a.close()
    a = start(old)
    check("the old version deletes one of the new version's", a("remove mail-secrets.json") == "= ok")
    del kept["mail-secrets.json"]
    b.close()
    b = start(new)
    check("the new version puts every file back on disk", b("disable").count(".") == len(kept))
    check("as they were", all((home / f).read_bytes().hex() == v for f, v in kept.items()))
    check("and nothing is left in the store", session.items("service", "Fusion") == 0, session.items("service", "Fusion"))
    check("the new version moves them in again", b("enable").count(".") == len(kept))
    a.close()
    a = start(old)
    same("the old version, on a home the new one moved in,", a)
    check("the old version puts them back too", a("disable").count(".") == len(kept) and session.items("service", "Fusion") == 0)
    a.close()
    b.close()


def keychain(session, old, new):
    service = "invented.desktop"
    a, b = (Talk(t / "debug/examples/keychain_try", service, session.env) for t in (old, new))
    check("desktop: the old version keeps two", a("write one first") == a("write two second") == "= ok")
    check("desktop: the new version reads them", b("read one") == "= first" and b("read two") == "= second")
    check("desktop: the new version changes one", b("write one changed") == "= ok" and a("read one") == "= changed")
    check("desktop: it isn't there twice", session.items("service", service, "username", "one") == 1)
    check("desktop: the new version deletes one", b("remove two") == "= ok" and a("read two").startswith("!"))
    check("desktop: the new version adds one", b("write three third") == "= ok")
    check("desktop: the old version reads, changes and deletes it",
          a("read three") == "= third" and a("write three again") == "= ok" and b("read three") == "= again"
          and a("remove three") == "= ok" and b("read three").startswith("!"))
    check("desktop: deleting what isn't there is fine", b("remove none") == "= ok")
    a.close()
    b.close()


def odd_messages(session, old, new):
    wire = Wire(session.socket)
    for which, name in ((old, "old"), (new, "new")):
        for kind in ("flag", "field"):
            before = wire.names()
            t = Talk(which / "debug/examples/vault_try", session.folder / "none", session.env)
            t("probe")
            for to in (n for n in wire.names() - before if n.startswith(":")):
                wire.odd(to, **{kind: True})
            time.sleep(0.5)
            answer = t("probe", wait=5)
            if name == "new":
                check(f"after a message with an unknown {kind}, the new version still reaches the store", answer == "= ok", answer)
            else:
                print(f"      after a message with an unknown {kind}, the old version says: {answer}")
            t.close()


def main():
    if len(sys.argv) != 3:
        raise SystemExit(__doc__)
    old, new = (Path(p).resolve() for p in sys.argv[1:])
    missing = [p for p in ("dbus-daemon", "gnome-keyring-daemon", "secret-tool") if not shutil.which(p)]
    if missing:
        raise SystemExit(f"not installed: {', '.join(missing)}")
    with tempfile.TemporaryDirectory(prefix="ss-", dir=os.environ.get("TMPDIR")) as folder:
        session = Session(Path(folder))
        try:
            vault(session, old, new)
            if all((t / "debug/examples/keychain_try").exists() for t in (old, new)):
                keychain(session, old, new)
            odd_messages(session, old, new)
        finally:
            session.stop()
    print(f"{len(FAILED)} wrong" if FAILED else "all as they should be")
    return 1 if FAILED else 0


if __name__ == "__main__":
    sys.exit(main())
