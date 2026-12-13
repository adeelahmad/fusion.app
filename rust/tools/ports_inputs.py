"""Writes rust/ports/inputs.jsonl: the real inputs the ports unit is recorded on, for
`rust-anything record rust/ports --inputs rust/ports/inputs.jsonl` under settings_env.sh.

The scenes come in order: ports taken by this process, by a pytts web app left over (claim stops it),
by another pytts and by another program, each on its own port in 18900-18999.
"""

import json
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "rust" / "ports" / "inputs.jsonl"
cases = []


def call(fn, *args):
    cases.append({"fn": fn, "args": list(args)})


def main() -> None:
    call("constants")
    call("eaddrinuse")
    for cmd in [[], ["pytts"], ["pytts", "ui"], ["/usr/local/bin/pytts", "api", "--port", "1"],
                ["python3", "-m", "pytts", "serve"], ["python3", "-m", "pytts", "--debug", "watch", "x"],
                ["python3", "-m", "pytts", "-v"], ["python3", "-m", "pytts", "transcribe", "a.mp3"],
                ["python3", "pytts", "ui"], ["x", "y", "pytts", "ui"], ["-m", "pytts", "ui"], ["pytts", "-m", "api"],
                ["python3", "-m", "pytts.cli", "ui"], ["python", "/opt/pytts", "--x", "--", "ui"],
                ["node", "server.js"], ["bash", "-c", "pytts ui"], ["pytts", "UI"], ["pytts", "serve", "ui"],
                ["python3", "-m", "pytts", "-m", "pytts", "api"], ["C:\\pytts\\pytts.exe", "ui"], ["pytts", ""]]:
        call("role", cmd)
    for host in ("", "127.0.0.1", "0.0.0.0", "localhost", "::1", "::"):
        call("free", host, 18900)
    for port in (0, 18901, 65535, 65536, -1):
        call("free", "127.0.0.1", port)
    call("free", "example.org", 18900)
    # taken by this process
    call("occupy", 18901)
    for host in ("127.0.0.1", "", "0.0.0.0", "localhost"):
        call("free", host, 18901)
    call("holder", 18901)
    call("claim", "127.0.0.1", 18901, "the API", "--port")
    call("release", 18901)
    call("free", "127.0.0.1", 18901)
    call("release", 18901)
    call("occupy", 20000)
    # a pytts web app left over: claim stops it
    call("spawn", "web", "ui", 18910)
    call("free", "127.0.0.1", 18910)
    call("holder", 18910)
    call("claim", "127.0.0.1", 18910, "the web app", "--port")
    call("free", "127.0.0.1", 18910)
    call("holder", 18910)
    # another pytts: claim says who
    call("spawn", "api", "api", 18911)
    call("holder", 18911)
    call("claim", "127.0.0.1", 18911, "the API", "--api-port")
    call("claim", "", 18911, "the API", "--port")
    call("stop_child", "api")
    call("free", "127.0.0.1", 18911)
    call("stop_child", "api")
    # another program
    call("spawn", "other", "", 18912)
    call("holder", 18912)
    call("claim", "127.0.0.1", 18912, "the web app", "--port")
    call("stop_child", "other")
    for name, role, port in (("serve", "serve", 18913), ("watch", "watch", 18914), ("cli", "transcribe", 18915)):
        call("spawn", name, role, port)
        call("holder", port)
        call("claim", "127.0.0.1", port, "the web app", "--port")
        call("stop_child", name)
    call("spawn", "twice", "ui", 18916)
    call("spawn", "twice", "ui", 18917)
    call("stop_child", "twice")
    call("holder", 18999)
    call("claim", "127.0.0.1", 18999, "the API", "--port")
    call("stop_missing")
    for err, text in ((98, "x"), (48, "Address already in use"), (13, "Permission denied"),
                      (2, "address ALREADY in use here"), (0, ""), (-1, "x")):
        call("in_use_os", err, text)
    call("in_use_other", "Address already in use")
    OUT.parent.mkdir(parents=True, exist_ok=True)
    with OUT.open("w", encoding="utf-8") as f:
        for c in cases:
            f.write(json.dumps(c, ensure_ascii=False) + "\n")
    print(f"{len(cases)} inputs -> {OUT.relative_to(REPO)}")


if __name__ == "__main__":
    main()
