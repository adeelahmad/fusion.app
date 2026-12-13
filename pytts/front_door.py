"""pytts's Rust front door (rust/app, ADR-019): `pytts serve`, `pytts api` and `pytts ui` hand over to it when it's
built. It serves the whole API itself (this Python's server doesn't run; PYTTS_STANDALONE=0 starts it behind the
front door again); the transcription runs are still this Python's until they're Rust's too.

Where it's looked for: PYTTS_FRONT_DOOR (a path), else rust/app/target/release/pytts in this checkout.
PYTTS_FRONT_DOOR=0 keeps the Python services. The original that the front door starts behind it (PYTTS_PARENT set)
never hands over again."""

import os
import subprocess
import sys
from pathlib import Path
from typing import List

SERVICES = ("serve", "api", "ui")


def binary() -> str:
    """The front door's program, or '' (not built, turned off, or this is the original behind it)."""
    want = os.environ.get("PYTTS_FRONT_DOOR", "").strip()
    if want == "0" or os.environ.get("PYTTS_PARENT"):
        return ""
    name = "pytts.exe" if os.name == "nt" else "pytts"
    cands = [want] if want else []
    cands.append(str(Path(__file__).resolve().parent.parent / "rust" / "app" / "target" / "release" / name))
    for c in cands:
        if c and os.path.isfile(c) and os.access(c, os.X_OK):
            return c
    return ""


def stale(exe: str) -> bool:
    """Whether the front door's source changed after it was built (it's built again with cargo)."""
    try:
        built = os.path.getmtime(exe)
        root = Path(exe).resolve().parents[3]  # rust/app/target/release/pytts -> rust
        return any(p.stat().st_mtime > built for p in root.glob("*/src/**/*.rs"))
    except (OSError, IndexError):
        return False


def hand_over(argv: List[str]) -> None:
    """`pytts serve|api|ui ...` run by the front door when it's here (this process becomes it); back when it isn't."""
    if not argv or argv[0] not in SERVICES:
        return
    exe = binary()
    if not exe:
        return
    if stale(exe):
        print(f"pytts: the Rust front door ({exe}) is older than its source: build it again with "
              f"cd {Path(exe).resolve().parents[2]} && cargo build --release", file=sys.stderr, flush=True)
    # the same Python for the original behind it and for the transcription runs
    os.environ.setdefault("PYTTS_PYTHON", sys.executable)
    if os.name == "nt":  # (no exec: run it, and end with it)
        sys.exit(subprocess.call([exe, *argv]))
    os.execv(exe, [exe, *argv])
