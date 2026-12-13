"""pytts.ports as the Rust port is held to it: rust-anything records these functions and diffs the port.

ports works on what runs on this machine, so the probe sets the scene itself and keeps the recording
to it: it listens on a port (occupy), or starts small child processes that listen on one with a
command line that runs pytts <role> or another program (spawn), all on ports 18900-18999 and the
hosts in HOSTS, so the answers are the same at every run. A holder's pid comes back as the name of
the child it is, SystemExit as PortsExit with the same text. Run under rust/tools/settings_env.sh.
"""

import errno
import socket
import subprocess
import sys
import time
from pathlib import Path
from typing import Any, Dict, List, Optional

sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from pytts import ports as P  # noqa: E402

HOSTS = ("", "127.0.0.1", "0.0.0.0", "localhost", "::1", "::")
LOW, HIGH = 18900, 18999
CHILD = (
    "import os, socket, sys, time\n"
    "s = socket.socket()\n"
    "s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)\n"
    "s.bind(('127.0.0.1', int(sys.argv[-1])))\n"
    "s.listen()\n"
    "parent = os.getppid()\n"
    "while os.getppid() == parent:\n"
    "    time.sleep(0.2)\n"
)

_held: Dict[int, socket.socket] = {}
_children: Dict[str, subprocess.Popen] = {}


class PortsExit(Exception):
    """ports raised SystemExit with this text."""


def _port(port: int) -> int:
    if not isinstance(port, int) or isinstance(port, bool) or not LOW <= port <= HIGH:
        raise ValueError(f"the probe uses ports {LOW}-{HIGH}")
    return port


def _host(host: str) -> str:
    if host not in HOSTS:
        raise ValueError(f"the probe uses the hosts {', '.join(map(repr, HOSTS))}")
    return host


def _named(text: str) -> str:
    """The text with each child's pid as <its name>."""
    for name, child in _children.items():
        text = text.replace(f"pid {child.pid}", f"pid <{name}>").replace(f"kill {child.pid}", f"kill <{name}>")
    return text


def constants() -> List[int]:
    return [P.IN_USE, P.RESTART]


def role(cmd: List[str]) -> str:
    return P._role(cmd)


def free(host: str, port: int) -> bool:
    return P.free(_host(host), port)


def occupy(port: int) -> bool:
    """This process listens on 127.0.0.1:port (False when it can't)."""
    _port(port)
    if port in _held:
        return True
    s = socket.socket()
    try:
        s.bind(("127.0.0.1", port))
        s.listen()
    except OSError:
        s.close()
        return False
    _held[port] = s
    return True


def release(port: int) -> bool:
    s = _held.pop(_port(port), None)
    if s is None:
        return False
    s.close()
    return True


def spawn(name: str, pytts_role: str, port: int) -> bool:
    """A child listening on 127.0.0.1:port whose command line runs `pytts <pytts_role>` ('' for another
    program); True once it listens."""
    _port(port)
    if name in _children and _children[name].poll() is None:
        raise ValueError(f"child {name} is running")
    args = ["-m", "pytts", pytts_role] if pytts_role else ["other"]
    _children[name] = subprocess.Popen(["python3", "-c", CHILD, *args, str(port)], stdin=subprocess.DEVNULL,
                                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(200):
        if not P.free("127.0.0.1", port):
            return True
        if _children[name].poll() is not None:
            return False
        time.sleep(0.05)
    return False


def holder(port: int) -> Optional[Dict[str, Any]]:
    h = P.holder(_port(port))
    if h is None:
        return None
    child = next((n for n, c in _children.items() if c.pid == h["pid"]), None)
    return {"child": child, "name": h["name"], "cmdline": h["cmdline"], "pytts": h["pytts"]}


def claim(host: str, port: int, what: str, other_port: str) -> None:
    try:
        P.claim(_host(host), _port(port), what, other_port)
    except SystemExit as e:
        raise PortsExit(_named(str(e))) from None


def stop_child(name: str) -> bool:
    return P.stop(_children.pop(name).pid)


def stop_missing() -> bool:
    """stop() of a process that doesn't exist (it is gone, so that counts)."""
    return P.stop(2 ** 31 - 1)


def in_use_os(err: int, text: str) -> bool:
    return P.in_use(OSError(err, text))


def in_use_other(text: str) -> bool:
    return P.in_use(ValueError(text))


def eaddrinuse() -> int:
    return errno.EADDRINUSE
