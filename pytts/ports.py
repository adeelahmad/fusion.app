"""The ports pytts listens on: whether one is free, and if not, who has it (a pytts web app, API or serve, or
another program). A pytts web app left over from an earlier run is stopped (it keeps nothing); anything else
is a clear message saying what to stop, or which other port to use. Also: the services `pytts serve` starts
stop by themselves when it's gone, so none is left holding a port."""

import errno
import os
import signal
import socket
import sys
import threading
import time
from typing import Any, Dict, List, Optional

IN_USE = 3     # exit code of a service that couldn't listen (its port is taken): not worth restarting
RESTART = 75   # exit code of a service asked to restart (System > Restart): pytts serve starts it again at once


def restart_self(role: str) -> None:
    """A service that stopped to restart: under pytts serve it exits with RESTART (serve starts it again);
    on its own it starts itself again, same command line."""
    import logging
    logging.getLogger("pytts").info("%s: restarting", role)
    logging.shutdown()
    if os.environ.get("PYTTS_SUPERVISOR"):
        raise SystemExit(RESTART)
    sys.stdout.flush()
    sys.stderr.flush()
    os.execv(sys.executable, [sys.executable, "-m", "pytts", *sys.argv[1:]])


def free(host: str, port: int) -> bool:
    """Could a server listen on host:port now (as aiohttp does: SO_REUSEADDR, so a closing socket doesn't count)?"""
    fam = socket.AF_INET6 if ":" in (host or "") else socket.AF_INET
    with socket.socket(fam, socket.SOCK_STREAM) as s:
        s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        try:
            s.bind((host or "0.0.0.0", port))
        except OSError as e:
            if e.errno in (errno.EADDRINUSE, errno.EACCES):
                return False
            raise
    return True


def _role(cmd: List[str]) -> str:
    """Which part of pytts a command line runs ('' when it isn't pytts)."""
    for i, a in enumerate(cmd):
        if (a == "pytts" and i and cmd[i - 1] == "-m") or (os.path.basename(a) == "pytts" and i <= 1):
            rest = [x for x in cmd[i + 1:] if not x.startswith("-")]
            return rest[0] if rest and rest[0] in ("ui", "api", "serve", "watch") else "pytts"
    return ""


def holder(port: int) -> Optional[Dict[str, Any]]:
    """The process listening on this port, when this user can see it: pid, name, command, and its pytts role."""
    try:
        import psutil
    except ImportError:
        return None
    me = os.getpid()
    procs = []
    for p in psutil.process_iter(["pid", "name", "cmdline"]):
        try:
            cmd = p.info.get("cmdline") or []
        except Exception:
            cmd = []
        procs.append((0 if any("pytts" in c for c in cmd) else 1, p, cmd))  # pytts first: quicker
    for _, p, cmd in sorted(procs, key=lambda x: x[0]):
        if p.pid == me:
            continue
        try:
            conns = p.net_connections(kind="inet") if hasattr(p, "net_connections") else p.connections(kind="inet")
        except Exception:  # someone else's process, or gone
            continue
        for c in conns:
            if c.status == psutil.CONN_LISTEN and c.laddr and c.laddr.port == port:
                return {"pid": p.pid, "name": p.info.get("name") or "", "cmdline": " ".join(cmd), "pytts": _role(cmd)}
    return None


def stop(pid: int, timeout: float = 8) -> bool:
    try:
        import psutil
        p = psutil.Process(pid)
        p.terminate()
        try:
            p.wait(timeout)
        except psutil.TimeoutExpired:
            p.kill()
            p.wait(3)
        return True
    except ImportError:
        try:
            os.kill(pid, signal.SIGTERM)
            return True
        except OSError:
            return False
    except Exception as e:  # gone already, or not ours to stop
        return type(e).__name__ == "NoSuchProcess"


def claim(host: str, port: int, what: str, other_port: str) -> None:
    """Make sure `what` can listen on host:port: an earlier pytts web app there is stopped; anything else ends
    with a message saying who has the port and what to do (SystemExit)."""
    if free(host, port):
        return
    h = holder(port)
    if h and h["pytts"] == "ui":
        print(f"pytts: an earlier pytts web app (pid {h['pid']}) still had port {port}: stopping it",
              file=sys.stderr, flush=True)
        if stop(h["pid"]):
            for _ in range(40):
                if free(host, port):
                    return
                time.sleep(0.25)
    if h and h["pytts"]:
        raise SystemExit(
            f"pytts: port {port} ({what}) is taken by another pytts (pid {h['pid']}: pytts {h['pytts']}). Stop that "
            f"one first - Ctrl-C where it runs, or kill {h['pid']}; if it's the background service: pytts service "
            f"uninstall - or use another port ({other_port})")
    who = f"{h['name'] or 'a program'} (pid {h['pid']})" if h else "another program"
    raise SystemExit(f"pytts: port {port} ({what}) is taken by {who}. Free it, or use another port ({other_port}); "
                     f"to see who has it: lsof -nP -iTCP:{port} -sTCP:LISTEN")


def in_use(e: BaseException) -> bool:
    return isinstance(e, OSError) and (e.errno == errno.EADDRINUSE or "address already in use" in str(e).lower())


def leave_with_parent(on_gone=None) -> None:
    """Started by a supervisor (PYTTS_SUPERVISOR = its pid: `pytts serve` for its services, the desktop app for
    `pytts serve`) or by the Rust front door (PYTTS_PARENT = its pid, for the Python original behind it): stop
    when it's gone (killed, crashed), instead of living on with the port. on_gone: what stopping is (default:
    SIGTERM to this process, which aiohttp takes as a graceful stop)."""
    parent = 0
    for name in ("PYTTS_SUPERVISOR", "PYTTS_PARENT"):
        try:
            pid = int(os.environ.get(name) or 0)
        except ValueError:
            continue
        if pid and os.getppid() == pid:
            parent = pid
            break
    if not parent:
        return

    def watch() -> None:
        while True:
            time.sleep(2)
            if os.getppid() != parent:
                if on_gone is not None:
                    on_gone()
                else:
                    os.kill(os.getpid(), signal.SIGTERM)
                return
    threading.Thread(target=watch, name="pytts-parent", daemon=True).start()


def exit_within(seconds: float, code: int, restart: bool = False) -> None:
    """A stop that hangs (a thread that never ends, a cleanup cut short) ends anyway after `seconds`: a process
    left behind keeps its ports (the node port above all) from the next pytts. Restarting on its own (no
    supervisor), it starts again instead. Once per process."""
    global _DEADLINE
    if _DEADLINE:
        return
    _DEADLINE = True

    def later() -> None:
        time.sleep(seconds)
        import logging
        logging.getLogger("pytts").warning("still stopping after %d s: leaving now", int(seconds))
        logging.shutdown()
        try:
            sys.stdout.flush()
            sys.stderr.flush()
        except Exception:
            pass
        if restart and not os.environ.get("PYTTS_SUPERVISOR"):
            try:
                os.execv(sys.executable, [sys.executable, "-m", "pytts", *sys.argv[1:]])
            except OSError:
                pass
        os._exit(code)
    threading.Thread(target=later, name="pytts-deadline", daemon=True).start()


_DEADLINE = False


def answers(port: int, timeout: float = 3.0) -> bool:
    """Something on this local port answers an HTTP request (a stuck process may still accept the connection)."""
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=timeout) as s:
            s.settimeout(timeout)
            s.sendall(b"GET /api/info HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
            return bool(s.recv(1))
    except OSError:
        return False


def stuck_holder(port: int) -> Optional[Dict[str, Any]]:
    """The pytts API holding this port, when it is stuck: none of its other ports answers (a stop that never
    finished, left behind by an earlier pytts). None when the port is free, held by something else, or held
    by a pytts that still works (that one is left alone)."""
    h = holder(port)
    if not h or h["pytts"] != "api":
        return None
    try:
        import psutil
        p = psutil.Process(h["pid"])
        conns = p.net_connections(kind="inet") if hasattr(p, "net_connections") else p.connections(kind="inet")
    except Exception:
        return None
    others = sorted({c.laddr.port for c in conns
                     if c.status == psutil.CONN_LISTEN and c.laddr and c.laddr.port != port})
    if any(answers(o) for o in others):
        return None
    return h
