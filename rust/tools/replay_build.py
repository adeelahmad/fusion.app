"""The HTTP replay's build, run without /tmp: the recording (rust/app-cases) was made with its fixture there.

    TMPDIR=/home/claude/scratch/tmp rust-anything app replay . \\
        --build "python3 -I $PWD/rust/tools/replay_build.py $PWD/rust/app/target/release/fusion"

(any build: the original is `... replay_build.py $PWD/rust/tools/original.sh`). It sets PARITY_FIXTURES
(/home/claude/scratch/fixtures when unset) for the build, so the fixture's recordings are copied to
PARITY_FIXTURES/pytts-rust-fixture/media (rust/app's prepare_fixture, rust/tools/original.sh) and the fresh
catalogue points at them (shift_fixture_dates.py). Then it starts the build on a port of its own and stands in
front of it on PORT, because nine recorded requests name /tmp folders (the fixture's recordings as a watched
folder, backup places that aren't there) and the build would look for them: on the way in, /tmp/pytts-<name>
in a request's target or text body becomes PARITY_FIXTURES/pytts-<name>, its Content-Length made to fit.
Nothing else is changed, and answers pass back byte for byte; the ones that name those folders compare through
the replay's normalizers (rust/app-cases/rust-anything.json: fixture-folders, and sandbox-folder for
rust-anything's own folder in TMPDIR).
"""

import os
import signal
import socket
import subprocess
import sys
import threading
import time
from urllib.parse import quote

RECORDED = b"/tmp/pytts-"
TEXT = (b"application/json", b"text/", b"application/x-www-form-urlencoded")


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Requests:
    """Reads one connection's requests, each passed on with the recorded folders mapped."""

    def __init__(self, sock: socket.socket, here: bytes):
        self.sock, self.buf = sock, b""
        self.here = here
        self.here_quoted = quote(here.decode()).encode()

    def fill(self) -> bool:
        data = self.sock.recv(65536)
        self.buf += data
        return bool(data)

    def until(self, marker: bytes) -> bytes:
        while marker not in self.buf:
            if not self.fill():
                raise EOFError
        part, self.buf = self.buf.split(marker, 1)
        return part

    def exactly(self, n: int) -> bytes:
        while len(self.buf) < n:
            if not self.fill():
                raise EOFError
        part, self.buf = self.buf[:n], self.buf[n:]
        return part

    def mapped(self, data: bytes) -> bytes:
        data = data.replace(RECORDED, self.here + b"/pytts-")
        return data.replace(b"%2Ftmp%2Fpytts-", self.here_quoted.replace(b"/", b"%2F") + b"%2Fpytts-")

    def next(self) -> bytes:
        """The next request as it goes on (EOFError when the client is done)."""
        while self.buf.startswith(b"\r\n"):  # (stray line ends between requests)
            self.buf = self.buf[2:]
        head = self.until(b"\r\n\r\n")
        line, *headers = head.split(b"\r\n")
        method, _, rest = line.partition(b" ")
        target, _, version = rest.rpartition(b" ")
        fields = [h.partition(b":") for h in headers]
        named = {k.strip().lower(): v.strip() for k, _, v in fields}
        if b"chunked" in named.get(b"transfer-encoding", b"").lower():
            body = b""
            while True:  # passed on as it came
                size_line = self.until(b"\r\n")
                body += size_line + b"\r\n"
                size = int(size_line.split(b";")[0].strip() or b"0", 16)
                if size == 0:
                    while True:
                        trailer = self.until(b"\r\n")
                        body += trailer + b"\r\n"
                        if not trailer:
                            break
                    break
                body += self.exactly(size + 2)
            out_head = head
        else:
            body = self.exactly(int(named.get(b"content-length", b"0") or b"0"))
            kind = named.get(b"content-type", b"").lower()
            if body and RECORDED in body and kind.startswith(TEXT):
                body = self.mapped(body)
            mapped_line = method + b" " + self.mapped(target) + b" " + version
            kept = [k + b":" + v for k, _, v in fields if k.strip().lower() != b"content-length"]
            if b"content-length" in named:
                kept.append(b"Content-Length: " + str(len(body)).encode())
            out_head = b"\r\n".join([mapped_line, *kept])
        return out_head + b"\r\n\r\n" + body


def pump(src: socket.socket, dst: socket.socket) -> None:
    """The build's answers, byte for byte."""
    try:
        while data := src.recv(65536):
            dst.sendall(data)
    except OSError:
        pass
    finally:
        for s in (dst, src):
            try:
                s.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass


def serve(client: socket.socket, inner: int, here: bytes) -> None:
    try:
        upstream = socket.create_connection(("127.0.0.1", inner))
    except OSError:
        client.close()
        return
    for s in (client, upstream):
        s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    threading.Thread(target=pump, args=(upstream, client), daemon=True).start()
    requests = Requests(client, here)
    try:
        while True:
            upstream.sendall(requests.next())
    except (EOFError, OSError, ValueError):
        pass
    finally:
        try:
            upstream.shutdown(socket.SHUT_WR)
        except OSError:
            pass


def main() -> int:
    if len(sys.argv) < 2:
        raise SystemExit(__doc__)
    fixtures = (os.environ.get("PARITY_FIXTURES") or "/home/claude/scratch/fixtures").rstrip("/")
    outer, inner = int(os.environ["PORT"]), free_port()
    env = {**os.environ, "PARITY_FIXTURES": fixtures, "PORT": str(inner)}
    child = subprocess.Popen(sys.argv[1:], env=env)
    signal.signal(signal.SIGTERM, lambda *_: (child.terminate(), sys.exit(0)))
    deadline = time.monotonic() + 300
    while True:  # listening on PORT once the build listens, so the replay's readiness is the build's
        if child.poll() is not None:
            return child.returncode
        with socket.socket() as s:
            if s.connect_ex(("127.0.0.1", inner)) == 0:
                break
        if time.monotonic() > deadline:
            child.terminate()
            raise SystemExit(f"replay_build: the build never listened on {inner}")
        time.sleep(0.05)
    listener = socket.socket()
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", outer))
    listener.listen(64)

    def watch() -> None:
        code = child.wait()
        os._exit(code if code >= 0 else 1)

    threading.Thread(target=watch, daemon=True).start()
    while True:
        client, _ = listener.accept()
        threading.Thread(target=serve, args=(client, inner, fixtures.encode()), daemon=True).start()


if __name__ == "__main__":
    sys.exit(main())
